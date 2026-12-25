//! Fallout3vitas's cooker: the one program a player runs. It asks for their Tale of Two
//! Wastelands folder (a folder picker, or the path given on the command line or dropped on
//! the exe), checks the files are there, and cooks the Fallout 3 profile with `nvv-cooker`
//! beside it: the Capital Wasteland and Fallout 3's add-ons, without the Mojave.
//!
//! It replaces cook-f3.bat, which asked the player to type or paste a path into a console
//! window and said nothing useful when the folder was the wrong one.
//!
//! Usage: Fallout3vitas-cooker.exe [<TTW folder>] [--only <step> | --from <step> | --list ...]
//! Anything it does not use itself is passed on to `nvv-cooker` unchanged.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Fallout 3's own masters through TTW, in load order. Those not in the folder are left out
/// (a copy without an add-on still cooks; TTW itself is required).
const F3_MASTERS: [&str; 7] = [
    "Fallout3.esm",
    "Anchorage.esm",
    "ThePitt.esm",
    "BrokenSteel.esm",
    "PointLookout.esm",
    "Zeta.esm",
    "TaleOfTwoWastelands.esm",
];

/// Where the last folder a player picked is remembered, beside the exe: the second run
/// offers it instead of asking again.
const REMEMBERED: &str = "last-game-folder.txt";

/// Where the Fallout 3 install is remembered, beside the exe. Tale of Two Wastelands does
/// not carry everything of Fallout 3's: its welcome screens are not in TTW's archives, nor
/// was its stand-by screen, and Fallout 3's menu theme is a loose file under `Music\` that
/// no archive holds, so a TTW folder alone gives New Vegas's theme [owner 2026-12-19].
const REMEMBERED_F3: &str = "last-fallout3-folder.txt";

fn main() {
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
    // As cook-f3.bat did: the cook writes profiles\F3\ beside the tools, not beside the
    // shortcut a player ran it from.
    let _ = std::env::set_current_dir(&here);

    println!("Fallout3vitas cooker");
    println!("Makes the Fallout 3 data for the Vita from your own Tale of Two Wastelands folder.");
    println!();

    // The command line: the first argument that is not an option is the folder; the rest go
    // to nvv-cooker (--only worlds, --from places, --list ...).
    let mut folder: Option<String> = None;
    let mut pass: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a.starts_with("--") {
            // The option and, where it has one, its value: both go on to nvv-cooker, so a
            // step's name is never taken for the game's folder.
            pass.push(a);
            if let Some(v) = args.next() {
                pass.push(v);
            }
        } else if folder.is_none() {
            folder = Some(a);
        } else {
            pass.push(a);
        }
    }

    let game = match folder {
        Some(f) => PathBuf::from(f.trim().trim_matches('"')),
        None => match ask_for_folder(&here) {
            Some(p) => p,
            None => {
                println!("No folder chosen, so there is nothing to cook.");
                pause();
                return;
            }
        },
    };

    // The plugins sit either in the folder itself or in its Data folder, as the bat allowed.
    let data = if game.join("FalloutNV.esm").is_file() || game.join("TaleOfTwoWastelands.esm").is_file() {
        game.clone()
    } else if game.join("Data").join("FalloutNV.esm").is_file() || game.join("Data").join("TaleOfTwoWastelands.esm").is_file() {
        game.join("Data")
    } else {
        game.join("Data")
    };

    if let Err(why) = check(&data) {
        println!("That folder cannot be cooked:");
        println!();
        println!("{why}");
        println!();
        println!("Picked: {}", game.display());
        println!("Looked in: {}", data.display());
        println!();
        println!("It wants the Fallout New Vegas folder you copied the TTW installer's output into,");
        println!("the one holding FalloutNV.esm and TaleOfTwoWastelands.esm (README.txt, step T2).");
        pause();
        return;
    }

    remember(&here, &game);

    // Only the masters this copy actually has, so a player missing an add-on still cooks.
    let mut mods: Vec<&str> = F3_MASTERS.iter().copied().filter(|m| data.join(m).is_file()).collect();
    // The Unofficial Patch, when the TTW installer put it there.
    if data.join("YUPTTW.esm").is_file() {
        mods.push("YUPTTW.esm");
    }
    let left_out: Vec<&str> = F3_MASTERS.iter().copied().filter(|m| !data.join(m).is_file()).collect();
    if !left_out.is_empty() {
        println!("Not in this copy, so left out of the cook: {}", left_out.join(", "));
    }

    // The second source: the player's own Fallout 3, for what TTW leaves out. Optional —
    // the cook goes on without it, with fewer welcome screens and New Vegas's theme.
    let f3 = fallout3_folder(&here);
    match &f3 {
        Some(p) => println!("Fallout 3 itself also read from {}", p.display()),
        None => println!("No Fallout 3 install given: the welcome screens and Fallout 3's own menu theme are skipped."),
    }
    println!();

    println!("Cooking Fallout 3 from {}", data.display());
    println!("Into {}", here.join("profiles").join("F3").join("cooked").display());
    println!("This takes hours. If it stops, run this again and it goes on from where it was.");
    println!();

    let tool = here.join(format!("nvv-cooker{}", std::env::consts::EXE_SUFFIX));
    if !tool.is_file() {
        println!("nvv-cooker{} is not beside this program ({}).", std::env::consts::EXE_SUFFIX, here.display());
        println!("Unzip the whole cooker folder and run it from there.");
        pause();
        return;
    }
    let mut cmd = Command::new(&tool);
    cmd.arg("--game").arg(&data).args(["--profile", "F3", "--mods"]).arg(mods.join(",")).arg("--f3-only").args(&pass);
    if let Some(p) = &f3 {
        cmd.env("NVV_F3DATA", p);
    }
    cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit()).current_dir(&here);
    let status = cmd.status();
    println!();
    match status {
        Ok(s) if s.success() => {
            println!("Done. Copy profiles\\F3\\cooked (without its _work folder) to the Vita as");
            println!("    ux0:data/newf3tas/profiles/F3/cooked");
            println!("and install Fallout3vitas.vpk. That is all it needs: with F3 the only");
            println!("profile on the card it is played without a profile.txt.");
        }
        Ok(s) => {
            println!("The cook stopped early ({s}). Run this again to go on from the step it was on.");
        }
        Err(e) => {
            println!("nvv-cooker would not start: {e}");
        }
    }
    pause();
}

/// What is missing for a Fallout 3 cook, in the player's words. Ok when the folder will do.
fn check(data: &Path) -> Result<(), String> {
    if !data.is_dir() {
        return Err(format!("There is no folder {}.", data.display()));
    }
    if !data.join("TaleOfTwoWastelands.esm").is_file() {
        if data.join("FalloutNV.esm").is_file() {
            return Err("TaleOfTwoWastelands.esm is not there: this is a plain New Vegas copy.\nRun the TTW installer and copy everything it made into this Data folder.".into());
        }
        if data.join("Fallout3.esm").is_file() {
            return Err("TaleOfTwoWastelands.esm is not there, only Fallout3.esm: this looks like\nthe original Fallout 3, not TTW. Fallout 3 runs through TTW here.".into());
        }
        return Err("Neither FalloutNV.esm nor TaleOfTwoWastelands.esm is there.".into());
    }
    if !data.join("FalloutNV.esm").is_file() {
        return Err("FalloutNV.esm is not there. TTW is a mod of New Vegas, so the folder needs\nNew Vegas's own files as well as the TTW installer's output.".into());
    }
    if !data.join("Fallout3.esm").is_file() {
        return Err("Fallout3.esm is not there. The TTW installer makes it; copy everything it\nmade into this Data folder (README.txt, step T2).".into());
    }
    let bsa = std::fs::read_dir(data).map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".bsa"))).unwrap_or(false);
    if !bsa {
        return Err("No .bsa archives are there: only the plugins were copied. The models, textures\nand voices live in the .bsa files, which the cook needs too.".into());
    }
    Ok(())
}

/// The Fallout 3 install's Data folder: what `NVV_F3DATA` already says, else the one
/// remembered from last time, else the usual places, else asked for (Enter skips it).
/// A Tale of Two Wastelands folder is not accepted here, since it is the thing being
/// stood in for.
fn fallout3_folder(here: &Path) -> Option<PathBuf> {
    let ok = |p: &Path| -> Option<PathBuf> {
        let d = if p.join("Fallout3.esm").is_file() { p.to_path_buf() } else { p.join("Data") };
        let is_f3 = d.join("Fallout3.esm").is_file() && !d.join("FalloutNV.esm").is_file();
        is_f3.then_some(d)
    };
    if let Some(p) = std::env::var_os("NVV_F3DATA").map(PathBuf::from).as_deref().and_then(ok) {
        return Some(p);
    }
    if let Some(p) = std::fs::read_to_string(here.join(REMEMBERED_F3)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).map(PathBuf::from).as_deref().and_then(ok) {
        return Some(p);
    }
    // The usual Steam and GOG places, on whichever drives exist.
    let tails = [
        "Program Files (x86)\\Steam\\steamapps\\common\\Fallout 3 goty",
        "Program Files (x86)\\Steam\\steamapps\\common\\Fallout 3",
        "SteamLibrary\\steamapps\\common\\Fallout 3 goty",
        "SteamLibrary\\steamapps\\common\\Fallout 3",
        "GOG Games\\Fallout 3",
        "Games\\Fallout 3",
    ];
    for drive in ["C:", "D:", "E:", "F:"] {
        for tail in tails {
            if let Some(p) = ok(Path::new(&format!("{drive}\\{tail}"))) {
                println!("Fallout 3 found at {}", p.display());
                remember_f3(here, &p);
                return Some(p);
            }
        }
    }
    println!("Tale of Two Wastelands leaves out some of Fallout 3's own menu art and its menu");
    println!("theme. Give your Fallout 3 folder to have those too, or press Enter to skip.");
    print!("Fallout 3 folder (Enter to skip): ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return None;
    }
    let t = line.trim().trim_matches('"');
    if t.is_empty() {
        return None;
    }
    match ok(Path::new(t)) {
        Some(p) => {
            remember_f3(here, &p);
            Some(p)
        }
        None => {
            println!("That folder has no Fallout3.esm of its own (or it is a TTW folder), so it is skipped.");
            None
        }
    }
}

/// Keeps the Fallout 3 folder for the next run.
fn remember_f3(here: &Path, data: &Path) {
    let _ = std::fs::write(here.join(REMEMBERED_F3), data.to_string_lossy().as_ref());
}

/// The folder, asked for with Windows' own folder picker, else typed in. None when the
/// player closed the picker without choosing.
fn ask_for_folder(here: &Path) -> Option<PathBuf> {
    let last = std::fs::read_to_string(here.join(REMEMBERED)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if let Some(l) = &last {
        if Path::new(l).is_dir() {
            println!("Last time you cooked from:");
            println!("    {l}");
            print!("Press Enter to use it again, or type a path (or P to pick a folder): ");
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            if std::io::stdin().read_line(&mut line).is_ok() {
                let t = line.trim().trim_matches('"');
                if t.is_empty() {
                    return Some(PathBuf::from(l));
                }
                if !t.eq_ignore_ascii_case("p") {
                    return Some(PathBuf::from(t));
                }
            }
        }
    }
    println!("Choose your Tale of Two Wastelands folder (the New Vegas folder you copied");
    println!("the TTW installer's output into). A picker is opening...");
    if let Some(p) = picker(last.as_deref()) {
        return Some(p);
    }
    // No picker (an old Windows, or it would not open): typed in instead.
    print!("Folder: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok()?;
    let t = line.trim().trim_matches('"').to_string();
    (!t.is_empty()).then(|| PathBuf::from(t))
}

/// Windows' folder picker, through PowerShell (on every Windows, and no window of our own to
/// write). None when it is closed, cancelled, or cannot be opened at all.
fn picker(start: Option<&str>) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let at = start.unwrap_or("");
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
         $d.Description = 'Your Tale of Two Wastelands folder (holds FalloutNV.esm and TaleOfTwoWastelands.esm, or a Data folder that does)'; \
         $d.ShowNewFolderButton = $false; \
         if ('{at}' -ne '' -and (Test-Path -LiteralPath '{at}')) {{ $d.SelectedPath = '{at}' }}; \
         if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ [Console]::Out.Write($d.SelectedPath) }}",
        at = at.replace('\'', "''")
    );
    let out = Command::new("powershell").args(["-NoProfile", "-STA", "-Command", &script]).stderr(Stdio::null()).output().ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!p.is_empty()).then(|| PathBuf::from(p))
}

/// Keeps the folder for next time; a failure here is not worth a word.
fn remember(here: &Path, game: &Path) {
    let _ = std::fs::write(here.join(REMEMBERED), game.to_string_lossy().as_bytes());
}

/// Holds the window open, so a player who double-clicked can read what it said.
fn pause() {
    println!();
    print!("Press Enter to close.");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
}
