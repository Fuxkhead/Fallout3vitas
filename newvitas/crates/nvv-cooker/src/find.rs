//! Finding games on a PC: Steam's libraries, the installers' registry keys, GOG's and the
//! Epic Games launcher's folders. Shared by the cooker and the program that starts it.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Where Steam is installed (from the registry, else its usual folder).
pub fn steam_dirs() -> Vec<PathBuf> {
    let mut steams: Vec<PathBuf> = Vec::new();
    for (key, value) in [(r"HKCU\Software\Valve\Steam", "SteamPath"), (r"HKLM\SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath")] {
        if let Some(p) = reg_value(key, value) {
            steams.push(PathBuf::from(p));
        }
    }
    steams.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
    steams.retain(|p| p.is_dir());
    steams.dedup();
    steams
}

/// The library folders `libraryfolders.vdf` names.
pub fn libraries(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|l| l.trim().strip_prefix("\"path\""))
        .map(|rest| PathBuf::from(rest.trim().trim_matches('"').replace("\\\\", "\\")))
        .collect()
}

/// A registry value read with Windows' own `reg query` (no crate, no rights needed).
pub fn reg_value(key: &str, value: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let out = Command::new("reg").args(["query", key, "/v", value]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().find_map(|l| {
        let l = l.trim();
        let rest = l.strip_prefix(value)?.trim_start();
        let rest = rest.strip_prefix("REG_SZ").or_else(|| rest.strip_prefix("REG_EXPAND_SZ"))?;
        Some(rest.trim().to_string())
    })
}

/// The Data folder of a real Fallout 3 at or in `p`: Fallout3.esm with Fallout 3's own
/// texture archive beside it, and no New Vegas (a Tale of Two Wastelands folder has all of
/// Fallout 3's plugins, but it is what is being stood in for).
pub fn fallout3_data(p: &Path) -> Option<PathBuf> {
    [p.to_path_buf(), p.join("Data")].into_iter().find(|d| d.join("Fallout3.esm").is_file() && d.join("Fallout - Textures.bsa").is_file() && !d.join("FalloutNV.esm").is_file() && !d.join("TaleOfTwoWastelands.esm").is_file())
}

/// Fallout 3 where an installer put it: the registry's word, every Steam library, GOG, Epic,
/// then the usual folders of the drives there are.
pub fn fallout3() -> Option<PathBuf> {
    let keys = [
        (r"HKLM\SOFTWARE\WOW6432Node\Bethesda Softworks\Fallout3", "Installed Path"),
        (r"HKLM\SOFTWARE\Bethesda Softworks\Fallout3", "Installed Path"),
        (r"HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\1454315831", "path"),
        (r"HKLM\SOFTWARE\GOG.com\Games\1454315831", "path"),
    ];
    if let Some(d) = keys.iter().filter_map(|(k, v)| reg_value(k, v)).find_map(|p| fallout3_data(Path::new(&p))) {
        return Some(d);
    }
    let names = ["Fallout 3 goty", "Fallout 3", "Fallout 3 GOTY", "Fallout3", "Fallout 3 - Game of the Year Edition"];
    for steam in steam_dirs() {
        let vdf = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
        for lib in std::iter::once(steam.clone()).chain(libraries(&vdf)) {
            if let Some(d) = names.iter().find_map(|n| fallout3_data(&lib.join("steamapps").join("common").join(n))) {
                return Some(d);
            }
        }
    }
    if let Some(d) = epic_installs().iter().find_map(|p| fallout3_data(p)) {
        return Some(d);
    }
    let places = [r"SteamLibrary\steamapps\common", r"Steam\steamapps\common", r"Program Files (x86)\Steam\steamapps\common", r"Program Files (x86)\GOG Galaxy\Games", r"GOG Games", r"Games", r"Program Files\Epic Games", r"Epic Games", r"Program Files (x86)\Bethesda Softworks"];
    ('C'..='Z').flat_map(|d| places.iter().map(move |p| PathBuf::from(format!("{d}:\\{p}")))).filter(|p| p.is_dir()).find_map(|p| names.iter().find_map(|n| fallout3_data(&p.join(n))))
}

/// The folders the Epic Games launcher installed games into, from its manifests.
fn epic_installs() -> Vec<PathBuf> {
    let program_data = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    let manifests = program_data.join("Epic").join("EpicGamesLauncher").join("Data").join("Manifests");
    std::fs::read_dir(manifests)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("item")))
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .filter_map(|t| json_string(&t, "InstallLocation"))
        .map(PathBuf::from)
        .collect()
}

/// The string value of `key` in a JSON text (its first occurrence), its escapes undone:
/// enough for the launcher's manifests without a JSON reader.
pub fn json_string(text: &str, key: &str) -> Option<String> {
    let at = text.find(&format!("\"{key}\""))?;
    let rest = &text[at + key.len() + 2..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                e => out.push(e),
            },
            c => out.push(c),
        }
    }
    None
}

/// The archives a folder with Tale of Two Wastelands in it must have for a cook that lacks
/// nothing: the two games' own, TTW's, and one for each add-on whose plugin is there.
pub fn missing_archives(data: &Path) -> Vec<(String, &'static str)> {
    const NEEDED: [(&str, &str); 11] = [
        ("Fallout - Meshes.bsa", "New Vegas's models"),
        ("Fallout - Textures.bsa", "New Vegas's textures"),
        ("Fallout - Textures2.bsa", "New Vegas's other textures and the letters"),
        ("Fallout - Misc.bsa", "New Vegas's menus"),
        ("Fallout - Sound.bsa", "New Vegas's sounds"),
        ("Fallout3 - Meshes.bsa", "Fallout 3's models"),
        ("Fallout3 - Textures.bsa", "Fallout 3's textures"),
        ("Fallout3 - Sound.bsa", "Fallout 3's sounds"),
        ("Fallout3 - Voices.bsa", "Fallout 3's voices"),
        ("TaleOfTwoWastelands - Main.bsa", "Tale of Two Wastelands' own files"),
        ("TaleOfTwoWastelands - Textures.bsa", "Tale of Two Wastelands' own textures"),
    ];
    let has = |n: &str| data.join(n).is_file();
    let mut out: Vec<(String, &'static str)> = NEEDED.iter().filter(|(n, _)| !has(n)).map(|&(n, w)| (n.to_string(), w)).collect();
    for addon in ["Anchorage", "ThePitt", "BrokenSteel", "PointLookout", "Zeta"] {
        if has(&format!("{addon}.esm")) && !has(&format!("{addon} - Main.bsa")) {
            out.push((format!("{addon} - Main.bsa"), "that add-on's models and textures"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, files: &[&str]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvv-find-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for f in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        d
    }

    /// An Epic Games manifest's install folder, its backslashes escaped as JSON writes them.
    #[test]
    fn reads_an_epic_manifests_install_folder() {
        let text = r#"{ "FormatVersion": 0, "DisplayName": "Fallout 3", "InstallLocation" : "D:\\Epic Games\\Fallout3", "x": "\u00e9" }"#;
        assert_eq!(json_string(text, "InstallLocation").as_deref(), Some(r"D:\Epic Games\Fallout3"));
        assert_eq!(json_string(text, "x").as_deref(), Some("\u{e9}"));
        assert_eq!(json_string(text, "Missing"), None);
    }

    #[test]
    fn steams_libraries_come_out_of_its_list() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"label\"\t\t\"\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"E:\\\\Games\"\n\t}\n}\n";
        assert_eq!(libraries(vdf), vec![PathBuf::from(r"C:\Program Files (x86)\Steam"), PathBuf::from(r"E:\Games")]);
    }

    /// The real game, with its Data folder or as it, and never a Tale of Two Wastelands folder.
    #[test]
    fn only_a_real_fallout_3_will_do() {
        let real = folder("real", &["Data/Fallout3.esm", "Data/Fallout - Textures.bsa"]);
        assert_eq!(fallout3_data(&real), Some(real.join("Data")));
        assert_eq!(fallout3_data(&real.join("Data")), Some(real.join("Data")));
        let ttw = folder("ttw", &["Data/Fallout3.esm", "Data/Fallout - Textures.bsa", "Data/FalloutNV.esm"]);
        assert_eq!(fallout3_data(&ttw), None);
        let bare = folder("bare", &["Data/Fallout3.esm"]);
        assert_eq!(fallout3_data(&bare), None);
        for d in [real, ttw, bare] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_missing_archive_is_named() {
        let d = folder("arch", &["Fallout - Meshes.bsa", "Fallout - Textures.bsa", "Fallout - Misc.bsa", "Fallout - Sound.bsa", "Fallout3 - Meshes.bsa", "Fallout3 - Textures.bsa", "Fallout3 - Sound.bsa", "Fallout3 - Voices.bsa", "TaleOfTwoWastelands - Main.bsa", "TaleOfTwoWastelands - Textures.bsa", "Zeta.esm"]);
        assert_eq!(missing_archives(&d).into_iter().map(|m| m.0).collect::<Vec<_>>(), vec!["Fallout - Textures2.bsa".to_string(), "Zeta - Main.bsa".to_string()]);
        let _ = std::fs::remove_dir_all(d);
    }
}
