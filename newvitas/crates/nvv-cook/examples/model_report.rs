//! What the game's own files say of some models, as text: each node and shape (where it
//! hangs, its place and turn, hidden or not), its shader, texture, blending and colours,
//! the particles, and for the animations how each bone of a head turns. For parts that are
//! drawn wrong on the Vita. Reads only.
//!
//! cargo run --release -p nvv-cook --example model_report -- <Data dir> <schema dir> <word>... > report.txt
//!
//! Every .nif and .kf in the folder's archives whose path has one of the words.

use fnv_nif::scene::{mesh_data, scene_objects, Decoded};
use fnv_nif::{NifFile, Schema};
use std::collections::BTreeMap;

fn n3(v: [f32; 3]) -> String {
    format!("({:.2} {:.2} {:.2})", v[0], v[1], v[2])
}

fn nif(path: &str, data: &[u8], schema: &Schema) {
    let file = match NifFile::parse(data, Some(schema)) {
        Ok(f) => f,
        Err(e) => return println!("== {path}: {e:?}"),
    };
    let dec = Decoded::new(&file, data, schema);
    println!("== {path}");
    let objects = scene_objects(&file, &dec);
    for o in &objects {
        let s = dec.get(o.block as i32);
        let flags = s.and_then(|s| s.int("flags")).unwrap_or(0);
        let r = o.transform.rotation.map(|x| format!("{x:.3}")).join(" ");
        println!(
            "{} {} {:?} under {:?} at {} turned [{r}] x{:.3}{}",
            o.block, o.type_name, o.name.as_deref().unwrap_or(""), o.parent, n3(o.transform.translation), o.transform.scale,
            if flags & 1 != 0 { " HIDDEN" } else { "" }
        );
        if o.is_node {
            continue;
        }
        let Some(s) = s else { continue };
        if let Some(d) = s.block_ref("data").and_then(|d| dec.get(d)) {
            let m = mesh_data(d);
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for p in &m.positions {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            let (mut c0, mut c1) = ([f32::MAX; 4], [f32::MIN; 4]);
            for c in &m.colors {
                for k in 0..4 {
                    c0[k] = c0[k].min(c[k]);
                    c1[k] = c1[k].max(c[k]);
                }
            }
            println!("    mesh {} vertices {} triangles box {} {} vertex colours {}", m.positions.len(), m.triangles.len(), n3(lo), n3(hi), if m.colors.is_empty() { "none".into() } else { format!("{c0:.2?}..{c1:.2?}") });
        }
        if let Some(k) = s.block_ref("skin_instance").and_then(|k| dec.get(k)) {
            let bones: Vec<&str> = k.refs("bones").unwrap_or(&[]).iter().filter_map(|&b| dec.get(b).and_then(|b| b.text("name"))).collect();
            println!("    skinned to {bones:?}");
        }
        props(&dec, &file, s.refs("properties").unwrap_or(&[]));
    }
    for (i, b) in file.blocks.iter().enumerate() {
        let particles = dec.is_a(i, "NiParticles");
        if !particles && !dec.is_a(i, "NiExtraData") {
            continue;
        }
        let Some(s) = dec.get(i as i32) else { continue };
        let name = s.text("name").unwrap_or("");
        if particles {
            println!("{i} {} {name:?} under {:?}", b.type_name, objects.iter().find(|o| o.children.contains(&i)).map(|o| o.block));
            props(&dec, &file, s.refs("properties").unwrap_or(&[]));
        } else if let Some(t) = s.text("string_data") {
            println!("{i} {} {name:?} = {t:?}", b.type_name);
        }
    }
    sequences(&file, &dec);
}

fn props(dec: &Decoded, file: &NifFile, list: &[i32]) {
    for &p in list {
        let Some(s) = dec.get(p) else { continue };
        let ty = &file.blocks[p as usize].type_name;
        let mut line = format!("    {ty}");
        for f in ["shader_type", "shader_flags", "shader_flags_2", "flags", "threshold"] {
            if let Some(v) = s.int(f) {
                line += &format!(" {f}={v:#x}");
            }
        }
        for f in ["emissive_color", "emissive_mult", "alpha", "specular_color", "falloff_start_opacity", "falloff_stop_opacity"] {
            if let Some(v) = s.get(f) {
                line += &format!(" {f}={v:?}");
            }
        }
        if let Some(t) = s.text("file_name") {
            line += &format!(" file={t:?}");
        }
        if let Some(l) = s.block_ref("texture_set").and_then(|t| dec.get(t)).and_then(|t| t.list("textures")) {
            line += &format!(" textures={l:?}");
        }
        println!("{line}");
    }
}

fn sequences(file: &NifFile, dec: &Decoded) {
    for q in fnv_nif::anim::sequences(file, dec) {
        println!("  sequence {:?} {:.3}..{:.3}", q.name.as_deref().unwrap_or(""), q.start_time, q.stop_time);
        for t in &q.tracks {
            let l = t.node_name.as_deref().unwrap_or("").to_ascii_lowercase();
            if !(l.contains("head") || l.contains("dome") || l.contains("neck") || l.contains("thrust") || l.contains("jet") || l.contains("flame")) {
                continue;
            }
            let fnv_nif::anim::TrackData::Transform(d) = &t.data else { continue };
            let at = |x: f32| format!("{:.3?} {}", d.rotation_at(x), d.translation.sample(x).map_or("no place".into(), n3));
            println!("    {:?} start {} | end {}", t.node_name.as_deref().unwrap_or(""), at(q.start_time), at(q.stop_time));
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: model_report <Data dir> <schema dir> <word>...");
        std::process::exit(2);
    }
    let words: Vec<String> = a[3..].iter().map(|w| w.to_ascii_lowercase()).collect();
    let schema = Schema::load_dir(std::path::Path::new(&a[2])).expect("the schema folder");
    let mut found: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut archives: Vec<_> = std::fs::read_dir(&a[1]).expect("the Data folder").flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bsa"))).collect();
    archives.sort();
    for path in archives {
        let Ok(mut bsa) = fnv_bsa::Archive::open(&path) else {
            eprintln!("{}: could not be read", path.display());
            continue;
        };
        let entries: Vec<(String, fnv_bsa::FileRecord)> = bsa
            .entries()
            .map(|e| (e.path().to_ascii_lowercase(), e.record.clone()))
            .filter(|(p, _)| (p.ends_with(".nif") || p.ends_with(".kf")) && words.iter().any(|w| p.contains(w.as_str())))
            .collect();
        eprintln!("{}: {} files", path.display(), entries.len());
        for (p, rec) in entries {
            if let Ok(d) = bsa.extract(&rec) {
                found.insert(p, d);
            }
        }
    }
    for (p, d) in &found {
        nif(p, d, &schema);
    }
    eprintln!("{} files told", found.len());
}
