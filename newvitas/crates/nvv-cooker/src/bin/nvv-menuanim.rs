//! Dumps the animation that moves Fallout 3's main-menu and loading-screen pictures.
//!
//! The motion is not in the menu's code or in a Scaleform movie: it is keyed in a NIF,
//! `meshes/interface/loading/loadinganim01.nif`, which drives both the start-up slides and
//! the pictures sliding in behind the main menu [the mod that disabled the intro screens
//! broke the main menu's slides with it; Nexus "Broken Loading Screen Slide FIX" traced a
//! broken slideshow to that file]. Reading its keys is how the port's own menu can move the
//! way the real one does instead of being matched by eye.
//!
//! Prints every sequence in the file with its tracks, and the tracks' keys in full, so a
//! person can read the real times, distances and transparency off the game's own data.
//! Nothing is cooked: this writes one text file and changes nothing in the cooked folder.
//!
//!     nvv-menuanim.exe <Data folder> <NIF schema folder> [nif path or out file]
//!
//! With no path it reads `loadinganim01.nif` and anything else under
//! `meshes/interface/loading/`.

use std::io::Write;
use std::path::PathBuf;

/// Where the pictures' motion lives, and the folder it sits in.
const DEFAULT: &str = "meshes\\interface\\loading\\loadinganim01.nif";
const FOLDER: &str = "meshes\\interface\\loading";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
            eprintln!("nvv-menuanim <Data folder> <NIF schema folder> [nif path]");
        eprintln!("  --list <folder>   what the archives hold under it, e.g. --list menus");
        eprintln!("  --text <path>     one file printed as text, e.g. a menu's XML");
        eprintln!("  --get <path>      one file pulled out as it is, into extracted\\");
        eprintln!("  --dds <path>      a picture's format and size (an archive path, or a file)");
        eprintln!("  --out <file>      where to write (default menu-anim.txt)");
        std::process::exit(2);
    }
    let data = PathBuf::from(&args[0]);
    let schema_dir = PathBuf::from(&args[1]);
    let mut want: Vec<String> = Vec::new();
    let mut out_file: Option<PathBuf> = None;
    // The menu's own definition is not a NIF: `--list` shows what the archives hold under a
    // folder, `--text` prints one file as text (the menus are XML).
    let mut list: Vec<String> = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    // Files to pull out of the archives as they are, into `extracted\` beside the exe.
    let mut gets: Vec<String> = Vec::new();
    // Pictures to report on: what format and size they are, which says whether the Vita's
    // loader can take them.
    let mut ddses: Vec<String> = Vec::new();
    let mut rest = args[2..].iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--out" => out_file = rest.next().map(PathBuf::from),
            "--list" => list.extend(rest.next().cloned()),
            "--text" => texts.extend(rest.next().cloned()),
            "--get" => gets.extend(rest.next().cloned()),
            "--dds" => ddses.extend(rest.next().cloned()),
            _ => want.push(a.clone()),
        }
    }
    let out_file = out_file.unwrap_or_else(|| PathBuf::from("menu-anim.txt"));

    let schema = match fnv_nif::schema::Schema::load_dir(&schema_dir) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("The NIF schema folder could not be read ({}): {e}", schema_dir.display());
            eprintln!("It is the `schemas\\nif` folder next to the cooker.");
            std::process::exit(1);
        }
    };

    // The archives are chosen by the plugins present, as the cook does it. The first name is
    // skipped when a plugin's own archives are gathered, so the base game goes first and
    // Fallout 3's and Tale of Two Wastelands' archives are reached through theirs.
    let order = ["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm", "YUPTTW.esm"];
    let present: Vec<&str> = order.iter().copied().filter(|p| data.join(p).is_file()).collect();
    if present.is_empty() {
        eprintln!("No Fallout plugin found in {} — is that the Data folder (or a TTW folder)?", data.display());
        std::process::exit(1);
    }
    let mut vfs = nvv_cook::Vfs::open(&data, &present);

    // Only listing or reading text: no NIF is read at all.
    let browsing = !list.is_empty() || !texts.is_empty() || !gets.is_empty() || !ddses.is_empty();
    // Without a path: the known file, then anything else keyed in that folder.
    if want.is_empty() && !browsing {
        want.push(DEFAULT.to_string());
        for f in vfs.list(FOLDER) {
            let l = f.to_ascii_lowercase();
            if l.ends_with(".nif") && !want.iter().any(|w| w.eq_ignore_ascii_case(&f)) {
                want.push(f);
            }
        }
    }

    let mut text = String::new();
    text += &format!("Fallout 3 menu and loading-screen animation, read from {}\n", data.display());
    text += &format!("Archives chosen by: {}\n", present.join(", "));
    for prefix in &list {
        let mut names = vfs.list(prefix);
        names.sort();
        text += &format!("\n=== {} files under {prefix}\n", names.len());
        for n in names {
            text += &format!("  {n}\n");
        }
    }
    for path in &texts {
        match vfs.read(path) {
            Some(b) => {
                text += &format!("\n=== {path} ({} bytes, as text)\n", b.len());
                text += &String::from_utf8_lossy(&b);
                text.push('\n');
            }
            None => text += &format!("\n=== {path}\nnot in the archives\n"),
        }
    }
    if !gets.is_empty() {
        let dir = std::path::Path::new("extracted");
        let made = std::fs::create_dir_all(dir).is_ok();
        text += &format!("\n=== {} files into {}\\\n", gets.len(), dir.display());
        for path in &gets {
            let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
            match (made, vfs.read(path)) {
                (true, Some(b)) => {
                    let n = b.len();
                    match std::fs::write(dir.join(name), b) {
                        Ok(()) => text += &format!("  {name} ({n} bytes)\n"),
                        Err(e) => text += &format!("  {name}: could not be written: {e}\n"),
                    }
                }
                (true, None) => text += &format!("  {name}: not in the archives\n"),
                (false, _) => text += &format!("  {name}: the extracted folder could not be made\n"),
            }
        }
    }
    for path in &ddses {
        // From the archives, or from disk when it is a cooked file being checked.
        let bytes = vfs.read(path).or_else(|| std::fs::read(path).ok());
        text += &format!("\n=== {path}\n");
        match bytes {
            Some(b) => {
                text += &format!("  {} bytes\n", b.len());
                match fnv_dds::DdsHeader::parse(&b) {
                    Ok(h) => {
                        text += &format!("  {}\n", h.pixel_format.describe().replace('\n', "\n  "));
                        match h.format() {
                            Ok(f) => text += &format!("  format: {}\n", f.name()),
                            Err(e) => text += &format!("  format: not understood: {e}\n"),
                        }
                        if let Some(r) = h.dx10_refusal() {
                            text += &format!("  DX10: {r}\n");
                        }
                    }
                    Err(e) => text += &format!("  not a DDS this reader understands: {e:?}\n"),
                }
            }
            None => text += "  neither in the archives nor a file on disk\n",
        }
    }
    let mut found = 0usize;
    for path in &want {
        match dump_one(&mut vfs, &schema, path) {
            Some(s) => {
                found += 1;
                text += &s;
            }
            None => text += &format!("\n=== {path}\nnot in the archives\n"),
        }
    }
    if found == 0 && !browsing {
        text += "\nNothing was read. `Fallout - Meshes.bsa` or Tale of Two Wastelands'\n";
        text += "`Fallout3 - Meshes.bsa` holds this file; check the folder given.\n";
    }
    print!("{text}");
    match std::fs::File::create(&out_file).and_then(|mut f| f.write_all(text.as_bytes())) {
        Ok(()) => println!("\nWritten to {}", out_file.display()),
        Err(e) => eprintln!("\nCould not write {}: {e}", out_file.display()),
    }
}

/// One NIF's sequences and their tracks. The tracks' contents are printed with `Debug`
/// rather than field by field: the shape of a track differs between NVForever revisions,
/// and the point here is to read the numbers, not to interpret them in code.
fn dump_one(vfs: &mut nvv_cook::Vfs, schema: &fnv_nif::schema::Schema, path: &str) -> Option<String> {
    let bytes = vfs.read(path)?;
    let mut s = format!("\n=== {path} ({} bytes)\n", bytes.len());
    let file = match fnv_nif::file::NifFile::parse(&bytes, Some(schema)) {
        Ok(f) => f,
        Err(e) => {
            s += &format!("could not be parsed: {e:?}\n");
            return Some(s);
        }
    };
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, schema);
    let seqs = fnv_nif::anim::sequences(&file, &dec);
    if seqs.is_empty() {
        s += "no animation sequences in this file\n";
        return Some(s);
    }
    for (i, q) in seqs.iter().enumerate() {
        s += &format!(
            "\n-- sequence {i}: {} | {:.3} to {:.3} s (length {:.3}), frequency {:.3}, cycle {} ({})\n",
            q.name.as_deref().unwrap_or("(unnamed)"),
            q.start_time,
            q.stop_time,
            (q.stop_time - q.start_time).max(0.0),
            q.frequency,
            q.cycle_type,
            match q.cycle_type {
                0 => "loop",
                1 => "reverse",
                _ => "clamp",
            }
        );
        if let Some(r) = &q.accum_root_name {
            s += &format!("   accumulation root: {r}\n");
        }
        for (t, k) in &q.text_keys {
            s += &format!("   text key {t:.3} s: {k}\n");
        }
        s += &format!("   {} tracks\n", q.tracks.len());
        for t in &q.tracks {
            s += &format!(
                "\n   node {} | controller {} | id {} | interpolator {} | priority {}\n",
                t.node_name.as_deref().unwrap_or("(none)"),
                t.controller_type.as_deref().unwrap_or("(none)"),
                t.controller_id.as_deref().unwrap_or("(none)"),
                t.interpolator_id.as_deref().unwrap_or("(none)"),
                t.priority.map_or("(none)".to_string(), |p| p.to_string())
            );
            // Where it moves to, what it fades to, and when it is shown at all.
            s += &format!("     data:   {:?}\n", t.data);
            if let Some(v) = &t.values {
                s += &format!("     values: {v:?}\n");
            }
            if let Some(b) = &t.bools {
                s += &format!("     shown:  {b:?}\n");
            }
        }
    }
    Some(s)
}
