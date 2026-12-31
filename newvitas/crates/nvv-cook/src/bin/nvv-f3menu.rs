//! nvv-f3menu: Fallout 3's own menu for the Vita, out of the player's Fallout 3 install
//! (`nvv_cook::f3menu`): the slides and the projector that shows them, the start screens, the
//! title, the menu's picture and music, the fonts, the menu's sounds, the loading icon, the
//! credits. The cooker's `menu` step.
//!
//! Usage: nvv-f3menu <Data dir> <cooked dir> <nif schema dir> <plugin>...
//! `NVV_F3DATA`: the Fallout 3 install's Data folder (Fallout3vitas-cooker finds it).

use std::path::PathBuf;

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 4 {
        eprintln!("usage: nvv-f3menu <Data dir> <cooked dir> <nif schema dir> <plugin>...");
        std::process::exit(2);
    }
    let (data, out, schema) = (PathBuf::from(&args[0]), PathBuf::from(&args[1]), PathBuf::from(&args[2]));
    let plugins: Vec<&str> = args[3..].iter().map(String::as_str).collect();
    let f3 = std::env::var_os("NVV_F3DATA").map(PathBuf::from).filter(|p| p.is_dir());
    println!("Fallout 3's own menu:");
    if f3.is_none() {
        println!("  your Fallout 3 was not given: only what the Tale of Two Wastelands folder has of it is used");
    }
    let made = match nvv_cook::f3menu::cook(&data, f3.as_deref(), &out, &schema, &plugins) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("the menu could not be written: {e}");
            std::process::exit(1);
        }
    };
    if !made.missing.is_empty() {
        println!("  MISSING, not found in your Fallout 3: {}", made.missing.join(", "));
    }
    // A menu no letter can be read of is no menu: the game drew none for a player whose copy
    // had no fonts, and nothing in the cook had said so.
    let there = (1..=8).filter(|n| out.join("ui").join("fonts").join(format!("font{n}.fnt")).is_file()).count();
    let needed = [3, 7].iter().all(|n| out.join("ui").join("fonts").join(format!("font{n}.fnt")).is_file() && out.join("ui").join("fonts").join(format!("font{n}.tex")).is_file());
    println!("Fallout 3's own menu: {} slides, {} start screens, title {}, music {}, projector {}, {} fonts ({there} in all)", made.slides, made.starts, yes(made.title), yes(made.music), yes(made.film), made.fonts);
    if !needed {
        eprintln!("No letters were cooked, so the game would show no text. The fonts are in \"Fallout - Textures.bsa\" of");
        eprintln!("your Fallout 3: check that its Data folder has that file (Steam: Properties, Installed Files, Verify).");
        std::process::exit(1);
    }
}

fn yes(b: bool) -> &'static str {
    if b { "yes" } else { "NO" }
}
