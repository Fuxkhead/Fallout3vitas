//! nvv-mid: the middle distance. For every cooked exterior cell (`cooked/exterior`), what of
//! it is drawn from afar, written to `cooked/mid` in the cooked cell format: its large opaque
//! objects (buildings, rocks, wrecks, walls) cut down to one small mesh in its textures'
//! colours, and a stand-in of a few triangles for every door, mailbox, fence and car
//! ([`nvv_cook::far`]). The Vita draws these in a ring past the loaded cells, where only the
//! game's few distant LOD objects stood before (New Vitas 0.6's `mid` step does the like:
//! 81.7M triangles to 2.57M, 35.7 MiB), and the stand-ins in the loaded cells too, from where
//! the things themselves stop.
//!
//! Usage: nvv-mid <cooked dir>
//! Run after the cells are cooked, before `nvv-texpak` or after it (textures are read from
//! the pack when there is one).

use nvv_cook::far;
use nvv_cooked::CookedCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(dir) = args.iter().find(|a| !a.starts_with('-')) else {
        eprintln!("usage: nvv-mid <cooked dir>");
        std::process::exit(2);
    };
    let cooked = PathBuf::from(dir);
    let t = std::time::Instant::now();
    let mut files = Vec::new();
    let ext = cooked.join(nvv_cooked::EXTERIOR_DIR);
    let Ok(shards) = std::fs::read_dir(&ext) else {
        eprintln!("nvv-mid: no cooked exterior cells in {}", ext.display());
        std::process::exit(1);
    };
    for shard in shards.flatten() {
        if let Ok(rd) = std::fs::read_dir(shard.path()) {
            files.extend(rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("nvc"))));
        }
    }
    files.sort();
    // Old middle-distance files go first (a cell cooked again may now have nothing large).
    let _ = std::fs::remove_dir_all(cooked.join(nvv_cooked::MID_DIR));
    let looks = far::Looks::new(&cooked);
    let doors = far::Doors::read(&cooked);
    println!("mid: {} doors that open in place", doors.count());
    let next = AtomicUsize::new(0);
    let (written, tris_in, tris_out, bytes) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let (things, stand_ins, standing) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(path) = files.get(i) else { break };
                let Ok((cell, _)) = CookedCell::from_file(path) else {
                    eprintln!("  {}: not read", path.display());
                    continue;
                };
                let (mid, made) = far::mid(&cell, &far::Standing::read(&cooked, &cell), &doors, &looks);
                tris_in.fetch_add(made.large_from, Ordering::Relaxed);
                standing.fetch_add(made.standing, Ordering::Relaxed);
                let Some(mid) = mid else { continue };
                tris_out.fetch_add(made.large, Ordering::Relaxed);
                things.fetch_add(made.things, Ordering::Relaxed);
                stand_ins.fetch_add(made.stand_ins, Ordering::Relaxed);
                let out = nvv_cooked::cell_path(&cooked, nvv_cooked::MID_DIR, cell.world, cell.grid);
                let packed = match mid.to_packed() {
                    Ok(p) => p,
                    Err(e) => {
                        eprintln!("  {}: {e}", out.display());
                        continue;
                    }
                };
                if let Some(parent) = out.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                match std::fs::write(&out, &packed) {
                    Ok(()) => {
                        written.fetch_add(1, Ordering::Relaxed);
                        bytes.fetch_add(packed.len(), Ordering::Relaxed);
                    }
                    Err(e) => eprintln!("  {}: {e}", out.display()),
                }
                let done = i + 1;
                if done % 500 == 0 {
                    println!("  {done} of {} cells", files.len());
                }
            });
        }
    });
    println!(
        "mid: {} of {} cells, {:.2}M triangles cut to {:.2}M ({:.2}M left to the game's own distant buildings), {} doors, fences, mailboxes and other things to stand-ins of {:.2}M, {:.1} MiB, {} textures averaged, in {:.1} s",
        written.load(Ordering::Relaxed),
        files.len(),
        tris_in.load(Ordering::Relaxed) as f64 / 1e6,
        tris_out.load(Ordering::Relaxed) as f64 / 1e6,
        standing.load(Ordering::Relaxed) as f64 / 1e6,
        things.load(Ordering::Relaxed),
        stand_ins.load(Ordering::Relaxed) as f64 / 1e6,
        bytes.load(Ordering::Relaxed) as f64 / 1048576.0,
        looks.count(),
        t.elapsed().as_secs_f32()
    );
}
