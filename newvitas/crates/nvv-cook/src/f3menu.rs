//! Fallout 3's own menu, out of the player's Fallout 3 install: its slides, start screens,
//! title, menu picture and music, its interface fonts, the sounds of its slides, its loading
//! icon and credits, and the moving parts of its slide projector ([`film`]).
//!
//! The game plays through Tale of Two Wastelands, whose folder holds New Vegas's files and
//! TTW's own under the same names: the title a cook found there was TTW's or a logo out of the
//! credits, the music New Vegas's, the loading icon New Vegas's roulette wheel, and a folder
//! without New Vegas's second texture archive gave no fonts at all (a player's cook,
//! 2026-12-28). Nothing here is ever taken from New Vegas's or TTW's own files: a file comes
//! out of the Fallout 3 install, else out of Fallout 3's archives as TTW installs them
//! (`Fallout3 - *.bsa`), or it is left as it is and said to be missing.
//!
//! A picture of the player's own goes over any of these: `menu-art/` beside the cooked folder
//! (`profiles/F3/menu-art/`), a file under the name it has in `ui/menu/`.

pub mod film;
mod genes;

use crate::Vfs;
use std::path::{Path, PathBuf};

/// Where a file came from, as told to the player.
const FROM_F3: &str = "your Fallout 3";
const FROM_TTW: &str = "Fallout 3's files in the TTW folder";

/// Fallout 3's `[Fonts]` as its own ini lists them, when the ini is not there.
const FONTS: [(u32, &str); 8] = [
    (1, "Textures\\Fonts\\Glow_Monofonto_Large.fnt"),
    (2, "Textures\\Fonts\\Monofonto_Large.fnt"),
    (3, "Textures\\Fonts\\Glow_Monofonto_Medium.fnt"),
    (4, "Textures\\Fonts\\Monofonto_VeryLarge02_Dialogs2.fnt"),
    (5, "Textures\\Fonts\\Fixedsys_Comp_uniform_width.fnt"),
    (6, "Textures\\Fonts\\Glow_Monofonto_VL_dialogs.fnt"),
    (7, "Textures\\Fonts\\Baked-in_Monofonto_Large.fnt"),
    (8, "Textures\\Fonts\\Glow_Futura_Caps_Large.fnt"),
];

/// The game's own start screens (`sWelcomeScreen1..4`) when its ini is not there.
const WELCOME: [&str; 4] = ["loading_screen01", "loading_screen_bethsoft", "loading_screen_BGS", "loading_screen_legal"];

/// The record header's flag "Displays In Main Menu" on a loading screen.
const MAIN_MENU: u32 = 0x400;

/// The sounds of the slides [observed: `loadinganim01.nif`'s text keys name the sounds,
/// Fallout3.esm's SOUN records their files] and of the menu's list.
const SOUNDS: [(&str, &str); 6] = [
    ("menu_slide_1", "sound\\fx\\ui\\loadscreen\\microfiche\\ui_loadscreen_microfiche_01.wav"),
    ("menu_first_1", "sound\\fx\\ui\\loadscreen\\initial\\ui_loadscreen_initial.wav"),
    ("menu_focus_1", "sound\\fx\\ui\\menu\\ui_menu_focus.wav"),
    ("menu_ok_1", "sound\\fx\\ui\\menu\\ui_menu_ok.wav"),
    ("menu_cancel_1", "sound\\fx\\ui\\menu\\ui_menu_cancel.wav"),
    ("menu_prevnext_1", "sound\\fx\\ui\\menu\\ui_menu_prevnext.wav"),
];

/// The value of `key` in an ini's text (its first line with one), whatever the case.
pub fn ini_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        let v = v.split(';').next().unwrap_or("").trim();
        (k.trim().eq_ignore_ascii_case(key) && !v.is_empty()).then(|| v.to_string())
    })
}

/// The fonts an ini lists (`sFontFile_<n>`).
pub fn ini_fonts(text: &str) -> Vec<(u32, String)> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            let k = k.trim();
            let n = k.get(..10).filter(|p| p.eq_ignore_ascii_case("sFontFile_")).and_then(|_| k.get(10..))?.parse().ok()?;
            let v = v.trim();
            (!v.is_empty()).then(|| (n, v.to_string()))
        })
        .collect()
}

/// A font whose letters can be drawn: both files read, the picture one of a size, and the
/// capitals and digits in it (one of the game's has capitals alone).
pub fn font_reads(fnt: &[u8], tex: &[u8]) -> Result<(), String> {
    let font = fnv_font::Font::parse(fnt).map_err(|e| format!("its letters do not read ({e})"))?;
    let tex = fnv_font::Tex::parse(tex).map_err(|e| format!("its picture does not read ({e})"))?;
    if tex.width == 0 || tex.height == 0 {
        return Err("its picture is empty".into());
    }
    let missing: String = ('0'..='9').chain('A'..='Z').filter(|&c| !font.glyph(c as u8).drawn()).collect();
    if !missing.is_empty() {
        return Err(format!("it has no {missing}"));
    }
    Ok(())
}

/// Where Fallout 3's own files are read from.
pub struct Sources {
    /// The install's Data folder, its archives and its `Fallout_default.ini`.
    f3: Option<(PathBuf, Vfs, Option<String>)>,
    /// Fallout 3's archives in the folder cooked from.
    ttw: Vfs,
}

/// The names in `dir` that start with `prefix` and are archives.
fn archives(dir: &Path, prefix: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            l.starts_with(prefix) && l.ends_with(".bsa")
        })
        .collect();
    out.sort_by_key(|n| n.to_ascii_lowercase());
    out
}

impl Sources {
    /// `data`: the folder cooked from; `f3`: the Fallout 3 install's Data folder.
    pub fn open(data: &Path, f3: Option<&Path>) -> Sources {
        let f3 = f3.and_then(|d| {
            let names = archives(d, "fallout - ");
            let vfs = Vfs::open_only(d, &names);
            if vfs.is_empty() {
                println!("  Fallout 3 at {}: no archives read there, so it is not used", d.display());
                return None;
            }
            println!("  Fallout 3: {} ({} archives)", d.display(), names.len());
            let ini = [d.join("..").join("Fallout_default.ini"), d.join("Fallout_default.ini")].iter().find_map(|p| std::fs::read(p).ok()).map(|b| b.iter().map(|&c| c as char).collect::<String>());
            if ini.is_none() {
                println!("  (its Fallout_default.ini is not beside the Data folder: the names it is known to hold are used)");
            }
            Some((d.to_path_buf(), vfs, ini))
        });
        Sources { f3, ttw: Vfs::open_only(data, &archives(data, "fallout3 - ")) }
    }

    pub fn has_install(&self) -> bool {
        self.f3.is_some()
    }

    fn ini(&self, key: &str) -> Option<String> {
        self.f3.as_ref().and_then(|f| f.2.as_deref()).and_then(|t| ini_value(t, key))
    }

    /// A file of Fallout 3's by its archive path, and where it came from: the install's
    /// archives, a loose file there that no archive has, then Fallout 3's archives in the
    /// TTW folder.
    pub fn read(&mut self, path: &str) -> Option<(Vec<u8>, &'static str)> {
        let path = path.to_ascii_lowercase().replace('/', "\\");
        if let Some((dir, vfs, _)) = self.f3.as_mut() {
            if let Some(b) = vfs.read(&path) {
                return Some((b, FROM_F3));
            }
            if let Ok(b) = std::fs::read(dir.join(path.replace('\\', std::path::MAIN_SEPARATOR_STR))) {
                return Some((b, FROM_F3));
            }
        }
        self.ttw.read(&path).map(|b| (b, FROM_TTW))
    }

    /// A loose file of the install, by its path under Data (`Music\Special\MainTitle.mp3`).
    fn loose(&self, path: &str) -> Option<Vec<u8>> {
        let (dir, ..) = self.f3.as_ref()?;
        std::fs::read(dir.join(path.replace(['\\', '/'], std::path::MAIN_SEPARATOR_STR))).ok()
    }
}

/// The pictures of the loading screens Fallout3.esm flags for the main menu, sorted, each
/// once: the menu's slides.
fn slides(data: &Path, plugins: &[&str]) -> Vec<String> {
    let Ok(store) = nvv_esm::Store::open(data, plugins, 1 << 20) else { return Vec::new() };
    let Some(f3) = plugins.iter().position(|p| p.eq_ignore_ascii_case("Fallout3.esm")) else { return Vec::new() };
    let mut out: Vec<String> = store
        .of_type(b"LSCR")
        .collect::<Vec<_>>()
        .iter()
        .filter(|l| (l.form_id >> 24) as usize == f3 && !l.deleted)
        .filter_map(|l| store.read(l).ok())
        .filter(|r| r.header.flags & MAIN_MENU != 0)
        .filter_map(|r| r.find(b"ICON"))
        .map(|d| d.iter().take_while(|&&b| b != 0).map(|&b| b as char).collect::<String>().to_ascii_lowercase().replace('/', "\\"))
        .filter(|t| !t.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// What a run came to.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Made {
    pub slides: usize,
    pub starts: usize,
    pub fonts: usize,
    pub title: bool,
    pub music: bool,
    pub film: bool,
    /// What Fallout 3 should have had and did not.
    pub missing: Vec<String>,
    /// The files of `menu-art/` used.
    pub own: Vec<String>,
}

/// Writes Fallout 3's menu into `out` (the cooked folder).
pub fn cook(data: &Path, f3: Option<&Path>, out: &Path, nif_schema: &Path, plugins: &[&str]) -> std::io::Result<Made> {
    let mut made = Made::default();
    let mut src = Sources::open(data, f3);
    let ui = out.join("ui");
    let (menu, loading) = (ui.join("menu"), ui.join("loading"));
    std::fs::create_dir_all(&menu)?;
    std::fs::create_dir_all(&loading)?;
    let art = out.parent().map(|p| p.join("menu-art"));
    let own = |name: &str| art.as_ref().and_then(|d| std::fs::read(d.join(name)).ok());

    // What an older cook left goes first: its slides may be more than these are, and New
    // Vegas's roulette is not Fallout 3's.
    let numbered = |n: &str, stem: &str| n.strip_prefix(stem).and_then(|r| r.strip_suffix(".dds")).is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()));
    let sweep = |dir: &Path, gone: &dyn Fn(&str) -> bool| {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if gone(&e.file_name().to_string_lossy().to_ascii_lowercase()) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    };

    // The slides behind the menu, which are the loading screens' pictures too.
    let mut names = f3.map(|d| slides(d, &["Fallout3.esm"])).unwrap_or_default();
    if names.is_empty() {
        names = slides(data, plugins);
    }
    let mut pictures = Vec::new();
    for n in &names {
        let path = format!("textures\\{}", n.trim_start_matches("textures\\"));
        match src.read(&path) {
            Some((b, from)) => pictures.push((path, b, from)),
            None => made.missing.push(path),
        }
    }
    if !pictures.is_empty() {
        sweep(&menu, &|n| numbered(n, "slide"));
        sweep(&loading, &|n| numbered(n, "screen"));
        for (i, (path, b, from)) in pictures.iter().enumerate() {
            let file = format!("slide{:02}.dds", i + 1);
            let mine = own(&file);
            std::fs::write(menu.join(&file), mine.as_ref().unwrap_or(b))?;
            if mine.is_some() {
                made.own.push(file);
            } else if *from != FROM_F3 {
                println!("  {file}: {path}, from {from}");
            }
            if i < 30 {
                std::fs::write(loading.join(format!("screen{:02}.dds", i + 1)), b)?;
            }
        }
        made.slides = pictures.len();
        // How many are meant: copied over an older cook on a card, that one's further slides
        // are still there, and are not to be shown.
        std::fs::write(menu.join("slides.txt"), format!("{}\n", made.slides))?;
        println!("  slides: {} ({})", made.slides, pictures.iter().map(|p| p.0.rsplit('\\').next().unwrap_or("").trim_end_matches(".dds").trim_start_matches("loading_")).collect::<Vec<_>>().join(", "));
    }

    // The menu's own picture: a bare plate the menu gives its green, unless it is the
    // player's own, which has its colours.
    let plate = menu.join("background-plate.txt");
    if let Some(b) = own("background.dds") {
        std::fs::write(menu.join("background.dds"), b)?;
        match own("background-plate.txt") {
            Some(t) => std::fs::write(&plate, t)?,
            None => drop(std::fs::remove_file(&plate)),
        }
        made.own.push("background.dds".into());
    } else {
        let name = src.ini("sMainMenuBackground").unwrap_or_else(|| "main_background".into());
        let path = format!("textures\\interface\\main\\{}.dds", name.trim_end_matches(".dds"));
        match src.read(&path) {
            Some((b, from)) => {
                std::fs::write(menu.join("background.dds"), b)?;
                std::fs::write(&plate, "the menu recolours this picture by its system colour\n")?;
                println!("  menu picture: {path}, from {from}");
            }
            None => made.missing.push(path),
        }
    }

    // The start screens, in the order shown: the game's first (`sWelcomeScreen1`, "Please
    // Stand By") comes last, right before the menu.
    let mut starts: Vec<String> = (0..WELCOME.len()).map(|k| src.ini(&format!("sWelcomeScreen{}", k + 1)).unwrap_or_else(|| WELCOME[k].to_string())).collect();
    starts.rotate_left(1);
    let last = starts.len();
    for (k, n) in starts.iter().enumerate() {
        let file = format!("welcome{:02}.dds", k + 1);
        let path = format!("textures\\interface\\loading\\{}.dds", n.to_ascii_lowercase().trim_end_matches(".dds"));
        let mine = own(&file).or_else(|| (k + 1 == last).then(|| own("standby.dds")).flatten());
        if let Some(b) = mine {
            std::fs::write(menu.join(&file), &b)?;
            made.own.push(file);
            made.starts += 1;
            continue;
        }
        match src.read(&path) {
            Some((b, from)) => {
                std::fs::write(menu.join(&file), &b)?;
                made.starts += 1;
                println!("  start screen {}: {path}, from {from}", k + 1);
            }
            None => {
                let _ = std::fs::remove_file(menu.join(&file));
                made.missing.push(path);
            }
        }
    }
    // Shown when there are no start screens at all.
    if let Some(b) = own("standby.dds").or_else(|| std::fs::read(menu.join(format!("welcome{last:02}.dds"))).ok()) {
        std::fs::write(menu.join("standby.dds"), b)?;
    }

    // The title.
    let path = "textures\\interface\\main\\main_title.dds";
    if let Some(b) = own("title.dds") {
        std::fs::write(menu.join("title.dds"), b)?;
        made.own.push("title.dds".into());
        made.title = true;
    } else if let Some((b, from)) = src.read(path) {
        std::fs::write(menu.join("title.dds"), b)?;
        println!("  title: {path}, from {from}");
        made.title = true;
    } else if let Some((b, from)) = src.read("textures\\interface\\credits\\fallout3logo.dds") {
        std::fs::write(menu.join("title.dds"), b)?;
        println!("  title: Fallout 3's logo out of its credits, from {from}");
        made.title = true;
        made.missing.push(path.into());
    } else {
        made.missing.push(path.into());
    }

    // The music: a loose file under Music, which no archive holds. In the TTW folder it is
    // New Vegas's, so without Fallout 3's own the menu is silent rather than wrong.
    let track = src.ini("SMainMenuMusicTrack").unwrap_or_else(|| "special\\maintitle.mp3".into());
    let theme = menu.join("theme.mp3");
    let own_theme = own("theme.mp3");
    if own_theme.is_some() {
        made.own.push("theme.mp3".into());
    }
    match own_theme.or_else(|| src.loose(&format!("Music\\{track}"))).or_else(|| src.loose("Music\\Special\\MainTitle.mp3")) {
        Some(b) if b.len() > 1024 => {
            println!("  music: Music\\{track} ({:.1} MiB)", b.len() as f64 / 1048576.0);
            std::fs::write(&theme, b)?;
            made.music = true;
        }
        _ => {
            let _ = std::fs::remove_file(&theme);
            made.missing.push(format!("Data\\Music\\{track}"));
        }
    }

    // Which pictures are the player's own, in their own colours: the others are films, which
    // take theirs from the glass behind them.
    // Written even when there are none, so that a copy to the card takes back an older one.
    let mut finished = String::new();
    if !made.own.is_empty() {
        println!("  your own, out of menu-art: {}", made.own.join(", "));
        let mut t = made.own.join("\n");
        if own("standby.dds").is_some() {
            t += "\nstandby.dds";
        }
        finished = t + "\n";
    }
    std::fs::write(menu.join("finished.txt"), finished)?;

    // The interface's fonts. One that does not read leaves the one there.
    let mut list = src.f3.as_ref().and_then(|f| f.2.as_deref()).map(ini_fonts).unwrap_or_default();
    if list.is_empty() {
        list = FONTS.iter().map(|&(n, f)| (n, f.to_string())).collect();
    }
    let fonts = ui.join("fonts");
    std::fs::create_dir_all(&fonts)?;
    for (n, file) in &list {
        let fnt = file.to_ascii_lowercase().replace('/', "\\");
        let tex = format!("{}_0_lod_a.tex", fnt.trim_end_matches(".fnt"));
        let (Some((f, from)), Some((t, _))) = (src.read(&fnt), src.read(&tex)) else {
            made.missing.push(fnt);
            continue;
        };
        match font_reads(&f, &t) {
            Ok(()) => {
                std::fs::write(fonts.join(format!("font{n}.fnt")), f)?;
                std::fs::write(fonts.join(format!("font{n}.tex")), t)?;
                made.fonts += 1;
                if from != FROM_F3 {
                    println!("  font {n}: {fnt}, from {from}");
                }
            }
            Err(e) => println!("  font {n}: {fnt} left out: {e}"),
        }
    }
    println!("  fonts: {} of {}", made.fonts, list.len());

    // The sounds: the slides' and the list's.
    let sound = out.join("sound");
    std::fs::create_dir_all(&sound)?;
    let mut sounds = 0;
    for (name, path) in SOUNDS {
        match src.read(path) {
            Some((b, _)) => {
                std::fs::write(sound.join(format!("{name}.wav")), b)?;
                sounds += 1;
            }
            None => made.missing.push(path.into()),
        }
    }
    println!("  sounds: {sounds} of {}", SOUNDS.len());

    // The credits: Fallout 3's text and its logos.
    if let Some(text) = src.loose("Credits.txt") {
        let dir = ui.join("credits");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("credits.txt"), nvv_cooked::text::decode_z(&text))?;
        let mut logos = 0;
        for n in ["falloutlogo.dds", "thirdpartylogos.dds"] {
            if let Some((b, _)) = src.read(&format!("textures\\interface\\credits\\{n}")) {
                std::fs::write(dir.join(n), b)?;
                logos += 1;
            }
        }
        println!("  credits: Fallout 3's own, {logos} pictures");
    } else {
        made.missing.push("Data\\Credits.txt".into());
    }

    let kept = kept_files(&mut src, &out.join("_work").join("beams-and-birds"));
    println!("  beams and birds: {kept} files of your Fallout 3's kept in cooked\\_work\\beams-and-birds");

    // The set the player's looks are made on.
    match genes::cook(&mut src, nif_schema, &ui) {
        Ok(l) => println!("  {l}"),
        Err(e) => {
            println!("  the Gene Projector: {e}");
            made.missing.push(genes::MODEL.into());
        }
    }

    // The projector and the loading icon, out of their models.
    match film::cook(&mut src, nif_schema, &menu, &loading) {
        Ok(lines) => {
            for l in lines {
                println!("  {l}");
            }
            made.film = true;
        }
        Err(e) => {
            println!("  the slides' moving parts: {e}");
            made.missing.push(film::MODEL.into());
        }
    }
    Ok(made)
}

/// The paths ending in one of `ends` written in a file (a menu's XML, a model's bytes).
fn paths_in(bytes: &[u8], ends: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = bytes
        .split(|b| !(b.is_ascii_alphanumeric() || b"\\/._- ()".contains(b)))
        .map(|w| String::from_utf8_lossy(w).trim().to_ascii_lowercase().replace('/', "\\"))
        .filter(|w| ends.iter().any(|e| w.len() > e.len() && w.ends_with(e)))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Fallout 3's own light beams and circling birds as its archives have them, with the pictures
/// they name. Kept beside the cook, not in it: how they fade, scroll and fly can only be read
/// from them.
fn kept_files(src: &mut Sources, dir: &Path) -> usize {
    let named = |p: &str| ["fxlightbeam", "fxlightray", "fxlightdust", "fxvulture"].iter().any(|n| p.contains(n));
    let mut want: Vec<String> = Vec::new();
    let mut lists: Vec<String> = Vec::new();
    for top in ["meshes\\effects\\"] {
        lists.extend(src.f3.as_ref().map(|f| f.1.list(top)).unwrap_or_default());
        lists.extend(src.ttw.list(top));
    }
    lists.sort();
    lists.dedup();
    want.extend(lists.iter().filter(|p| named(p)).cloned());
    let mut seen = std::collections::HashSet::new();
    let mut n = 0;
    while let Some(p) = want.pop() {
        if n >= 200 || !seen.insert(p.clone()) {
            continue;
        }
        let Some((b, _)) = src.read(&p) else { continue };
        if p.ends_with(".xml") || p.ends_with(".nif") {
            for f in paths_in(&b, &[".dds", ".nif", ".xml"]) {
                let top = if f.ends_with(".dds") { "textures\\" } else if f.ends_with(".nif") { "meshes\\" } else { "menus\\" };
                want.push(if f.starts_with(top) { f } else { format!("{top}{f}") });
            }
        }
        let to = dir.join(p.replace('\\', "__"));
        if std::fs::create_dir_all(dir).is_ok() && std::fs::write(to, b).is_ok() {
            n += 1;
        }
    }
    let _ = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(dir.join("list.txt"), lists.join("\r\n")));
    n
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_paths_a_menu_names_are_found() {
        let xml = br#"<nif name="x"><filename> Interface\Set\Set01.NIF </filename><image><filename>Interface/Shared/line.dds</filename></image>"#;
        assert_eq!(super::paths_in(xml, &[".dds", ".nif"]), ["interface\\set\\set01.nif", "interface\\shared\\line.dds"]);
    }
    use super::*;

    #[test]
    fn an_ini_is_read_whatever_its_case_and_its_remarks() {
        let t = "[MAIN]\r\nsMainMenuBackground=main_background\r\nSMainMenuMusicTrack = special\\maintitle.mp3 ; the theme\r\nsEmpty=\r\n";
        assert_eq!(ini_value(t, "smainmenubackground").as_deref(), Some("main_background"));
        assert_eq!(ini_value(t, "SMAINMENUMUSICTRACK").as_deref(), Some("special\\maintitle.mp3"));
        assert_eq!(ini_value(t, "sEmpty"), None);
        assert_eq!(ini_value(t, "sNone"), None);
    }

    #[test]
    fn the_fonts_of_an_ini_come_by_their_number() {
        let t = "[Fonts]\nsFontFile_1=Textures\\Fonts\\A.fnt\nsfontfile_7= Textures\\Fonts\\B.fnt \nsFontFile_x=C\nsFontFile_9=\n";
        assert_eq!(ini_fonts(t), vec![(1, "Textures\\Fonts\\A.fnt".to_string()), (7, "Textures\\Fonts\\B.fnt".to_string())]);
    }

    #[test]
    fn a_file_that_is_no_font_is_refused() {
        assert!(font_reads(b"not a font", b"nor a picture").is_err());
    }
}
