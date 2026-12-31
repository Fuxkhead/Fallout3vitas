//! Fallout3vitas's cooker: the one program a player runs. It finds the two folders it needs,
//! their Tale of Two Wastelands folder (which the game is played out of) and their real
//! Fallout 3 (whose menu, music and letters TTW does not carry), checks that nothing is
//! missing from them, and cooks Fallout 3 with the tools in its `tools` folder.
//!
//! Usage: Fallout3vitas-cooker.exe [<TTW folder>] [--fallout3 <Fallout 3 folder>]
//!                                 [--only <step> | --from <step> | --list ...]
//! Anything it does not use itself is passed on to `nvv-cooker` unchanged.

#[path = "../find.rs"]
mod find;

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
/// not carry everything of Fallout 3's: its start screens are not in TTW's archives, nor
/// was its stand-by screen, and Fallout 3's menu theme is a loose file under `Music\` that
/// no archive holds, so a TTW folder alone gives New Vegas's theme [owner 2026-12-19].
const REMEMBERED_F3: &str = "last-fallout3-folder.txt";

fn main() {
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
    // As cook-f3.bat did: the cook writes profiles\F3\ beside the tools, not beside the
    // shortcut a player ran it from.
    let _ = std::env::set_current_dir(&here);

    println!("Fallout3vitas cooker");
    println!("Makes the Fallout 3 data for the Vita from your own copy of the game.");
    println!();

    // The command line: the first argument that is not an option is the folder; the rest go
    // to nvv-cooker (--only worlds, --from places, --list ...).
    let Args { folder, fallout3, pass } = Args::read(std::env::args().skip(1));
    let Some(tool) = tool(&here) else {
        println!("The tools folder is not beside this program ({}).", here.display());
        println!("Unzip the whole cooker folder and run it from there.");
        pause();
        return;
    };
    // Only what the steps are: no folder is needed for that.
    if pass.iter().any(|a| a == "--list" || a == "--help" || a == "-h") {
        let _ = Command::new(&tool).args(&pass).status();
        return;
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

    // The plugins sit either in the folder itself or in its Data folder.
    let holds = |d: &Path| d.join("FalloutNV.esm").is_file() || d.join("TaleOfTwoWastelands.esm").is_file();
    let data = if holds(&game) { game.clone() } else { game.join("Data") };

    if let Err(why) = check(&data) {
        println!("That folder cannot be cooked:");
        println!();
        println!("{why}");
        println!();
        println!("Picked: {}", game.display());
        println!("Looked in: {}", data.display());
        println!();
        println!("It wants the Fallout New Vegas folder you copied the TTW installer's output into,");
        println!("the one holding FalloutNV.esm and TaleOfTwoWastelands.esm (README.txt, step 2).");
        pause();
        return;
    }

    remember(&here, REMEMBERED, &game);
    let missing = find::missing_archives(&data);
    if !missing.is_empty() {
        println!("That folder has not got everything. Missing from {}:", data.display());
        println!();
        for (name, what) in &missing {
            println!("    {name:36} {what}");
        }
        println!();
        println!("Without them the game comes out with things missing: letters, pictures or voices.");
        println!("Copy New Vegas's own .bsa files and everything the TTW installer made into that folder");
        println!("(README.txt, step 2), then run this again.");
        if !yes("Cook anyway? (y/N): ") {
            pause();
            return;
        }
        println!();
    }
    // The cook links the game's archives into its own folder, which one drive alone allows.
    if let (Some(a), Some(b)) = (drive(&here), drive(&data)) {
        if a != b {
            println!("The cooker is on {a} and the game folder on {b}. They must be on the same drive:");
            println!("move the cooker's folder to {b} and run it there.");
            pause();
            return;
        }
    }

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

    // The second folder: the player's own Fallout 3. Its menu, menu music, fonts and slides
    // are Fallout 3's, where the TTW folder's are New Vegas's or TTW's own.
    let f3 = fallout3_folder(&here, fallout3.as_deref());
    match &f3 {
        Some(p) => println!("Fallout 3's own menu, music and letters from {}", p.display()),
        None => {
            println!("NO FALLOUT 3 FOLDER: the menu will have no music and will lack some of its pictures.");
            println!("You can give it later and make only the menu again: Fallout3vitas-cooker.exe --only menu");
        }
    }
    println!();

    println!("Cooking Fallout 3 from {}", data.display());
    let out = here.join("profiles").join("F3").join("cooked");
    println!("Into {}", out.display());
    if pass.iter().any(|a| a == "--only") {
        println!("One step only.");
    } else {
        println!("This takes hours. If it stops, run this again and it goes on from where it was.");
    }
    println!();

    let mut cmd = Command::new(&tool);
    cmd.arg("--game").arg(&data).args(["--profile", "F3", "--mods"]).arg(mods.join(",")).arg("--f3-only");
    // Beside this program, not beside the tools.
    if !pass.iter().any(|a| a == "--out") {
        cmd.arg("--out").arg(&out);
    }
    cmd.args(&pass);
    match &f3 {
        Some(p) => cmd.env("NVV_F3DATA", p),
        None => cmd.env_remove("NVV_F3DATA"),
    };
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
        return Err("Fallout3.esm is not there. The TTW installer makes it; copy everything it\nmade into this Data folder (README.txt, step 2).".into());
    }
    let bsa = std::fs::read_dir(data).map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".bsa"))).unwrap_or(false);
    if !bsa {
        return Err("No .bsa archives are there: only the plugins were copied. The models, textures\nand voices live in the .bsa files, which the cook needs too.".into());
    }
    Ok(())
}

/// The real Fallout 3's Data folder: the one given, what `NVV_F3DATA` says, the one from last
/// time, the one its installer names, else asked for. A Tale of Two Wastelands folder will not
/// do: it is what is being stood in for.
fn fallout3_folder(here: &Path, given: Option<&str>) -> Option<PathBuf> {
    if let Some(g) = given {
        match find::fallout3_data(Path::new(g)) {
            Some(d) => {
                remember(here, REMEMBERED_F3, &d);
                return Some(d);
            }
            None => println!("{g} is not a Fallout 3 folder (Fallout3.esm and \"Fallout - Textures.bsa\", with no New Vegas in it)."),
        }
    }
    let known = std::env::var("NVV_F3DATA").ok().or_else(|| std::fs::read_to_string(here.join(REMEMBERED_F3)).ok());
    if let Some(d) = known.map(|s| PathBuf::from(s.trim())).filter(|p| !p.as_os_str().is_empty()).and_then(|p| find::fallout3_data(&p)) {
        return Some(d);
    }
    if let Some(d) = find::fallout3() {
        println!("Fallout 3 found: {}", d.display());
        remember(here, REMEMBERED_F3, &d);
        return Some(d);
    }
    println!("Your real Fallout 3 was not found on this PC. Its menu, menu music and letters come from");
    println!("it. Choose its folder (not the Tale of Two Wastelands one). A picker is opening...");
    let mut picked = picker(None, "Your real Fallout 3 folder (the one with Fallout3.exe), not the Tale of Two Wastelands one").or_else(|| typed("Fallout 3 folder (Enter to go on without): "));
    for _ in 0..3 {
        let p = picked?;
        if let Some(d) = find::fallout3_data(&p) {
            remember(here, REMEMBERED_F3, &d);
            return Some(d);
        }
        println!("{} has not got Fallout 3's own files in it (or it is a TTW folder).", p.display());
        picked = typed("Fallout 3 folder (Enter to go on without): ");
    }
    None
}

/// A folder typed in, None for an empty line.
fn typed(ask: &str) -> Option<PathBuf> {
    print!("{ask}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok()?;
    let t = line.trim().trim_matches('"');
    (!t.is_empty()).then(|| PathBuf::from(t))
}

/// A question answered with yes.
fn yes(ask: &str) -> bool {
    print!("{ask}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).is_ok() && matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// The drive a full path is on (`C:`); None where paths have none.
fn drive(p: &Path) -> Option<String> {
    let s = p.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let b = s.as_bytes();
    (b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic()).then(|| s[..2].to_ascii_uppercase())
}

/// `nvv-cooker`, which runs the steps: in the tools folder, or beside this program (a build
/// tree).
fn tool(here: &Path) -> Option<PathBuf> {
    let name = format!("nvv-cooker{}", std::env::consts::EXE_SUFFIX);
    [here.join("tools").join(&name), here.join(&name)].into_iter().find(|p| p.is_file())
}

/// What the command line says: the TTW folder, the Fallout 3 one, and the rest, which is
/// `nvv-cooker`'s.
#[derive(Debug, Default, PartialEq)]
struct Args {
    folder: Option<String>,
    fallout3: Option<String>,
    pass: Vec<String>,
}

impl Args {
    /// `nvv-cooker`'s options that stand alone; every other takes a value, so that a step's
    /// name is never taken for the game's folder.
    const ALONE: [&'static str; 6] = ["--list", "--copy", "--no-copy", "--help", "-h", "--f3-only"];

    fn read(mut args: impl Iterator<Item = String>) -> Args {
        let mut out = Args::default();
        while let Some(a) = args.next() {
            if a == "--fallout3" {
                out.fallout3 = args.next().map(|v| v.trim().trim_matches('"').to_string());
            } else if a.starts_with('-') {
                let alone = Self::ALONE.contains(&a.as_str());
                out.pass.push(a);
                if !alone {
                    out.pass.extend(args.next());
                }
            } else if out.folder.is_none() {
                out.folder = Some(a);
            } else {
                out.pass.push(a);
            }
        }
        out
    }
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
    // No picker (an old Windows, or it would not open): typed in instead.
    picker(last.as_deref(), "Your Tale of Two Wastelands folder (holds FalloutNV.esm and TaleOfTwoWastelands.esm, or a Data folder that does)").or_else(|| typed("Folder: "))
}

/// Windows' folder picker, through PowerShell (on every Windows, and no window of our own to
/// write). None when it is closed, cancelled, or cannot be opened at all.
fn picker(start: Option<&str>, about: &str) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let at = start.unwrap_or("");
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
         $d.Description = '{about}'; \
         $d.ShowNewFolderButton = $false; \
         if ('{at}' -ne '' -and (Test-Path -LiteralPath '{at}')) {{ $d.SelectedPath = '{at}' }}; \
         if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ [Console]::Out.Write($d.SelectedPath) }}",
        at = at.replace('\'', "''"),
        about = about.replace('\'', "''")
    );
    let out = Command::new("powershell").args(["-NoProfile", "-STA", "-Command", &script]).stderr(Stdio::null()).output().ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!p.is_empty()).then(|| PathBuf::from(p))
}

/// Keeps the folder for next time; a failure here is not worth a word.
fn remember(here: &Path, file: &str, folder: &Path) {
    let _ = std::fs::write(here.join(file), folder.to_string_lossy().as_bytes());
}

/// Holds the window open, so a player who double-clicked can read what it said.
fn pause() {
    println!();
    print!("Press Enter to close.");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(a: &[&str]) -> Args {
        Args::read(a.iter().map(|s| s.to_string()))
    }

    #[test]
    fn a_steps_name_is_not_the_games_folder() {
        assert_eq!(read(&["--only", "menu"]), Args { pass: vec!["--only".into(), "menu".into()], ..Default::default() });
        assert_eq!(read(&["--no-copy", r"C:\TTW", "--from", "mid"]), Args { folder: Some(r"C:\TTW".into()), pass: vec!["--no-copy".into(), "--from".into(), "mid".into()], ..Default::default() });
        assert_eq!(read(&["--fallout3", r"D:\F3", "--list"]), Args { fallout3: Some(r"D:\F3".into()), pass: vec!["--list".into()], ..Default::default() });
    }

    #[test]
    fn drives() {
        assert_eq!(drive(Path::new(r"\\?\c:\dev\x")).as_deref(), Some("C:"));
        assert_eq!(drive(Path::new(r"D:\")).as_deref(), Some("D:"));
        assert_eq!(drive(Path::new("/home/x")), None);
    }
}
