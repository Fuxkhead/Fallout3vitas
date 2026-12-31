//! nvv-shrink: a cooked folder made before the cooked geometry was packed by its columns
//! (`nvv_cooked::columns`, 2026-12-27) made smaller without cooking it again: every cell,
//! interior, far square and collision file, and the actor models' pack. Each is unpacked,
//! packed anew and unpacked again; only one that comes out byte for byte the same takes the
//! old one's place, so the game reads exactly what it read before. What is packed so already
//! is passed over (a cook makes its files so itself).
//!
//! The open world's squares are gone through once more: each piece of them is given the reach
//! its own size deserves ([`nvv_cooked::pieces`]). Nothing is lost, and a square done already
//! stays as it is.
//!
//! Usage: nvv-shrink <cooked dir> [--dry]     (`--dry`: says how much, changes nothing)

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

const MIB: f64 = 1048576.0;

/// `bytes` packed by their columns, when that is smaller and gives the same back. Err when
/// they do not read, or do not come out the same.
fn smaller(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    if bytes.get(..4) == Some(nvv_cooked::columns::MAGIC) {
        return Ok(None);
    }
    let raw = nvv_cooked::unpack(bytes).map_err(|e| e.to_string())?;
    let new = nvv_cooked::pack(&raw);
    if new.len() >= bytes.len() {
        return Ok(None);
    }
    match nvv_cooked::unpack(&new) {
        Ok(again) if again[..] == raw[..] => Ok(Some(new)),
        _ => Err("does not come out the same: left as it was".into()),
    }
}

/// An open-world square's pieces given their reach, and packed. None when it has them so.
fn sorted(bytes: &[u8]) -> Result<Option<(Vec<u8>, nvv_cooked::pieces::Sorted)>, String> {
    let mut cell = nvv_cooked::CookedCell::from_bytes(bytes).map_err(|e| e.to_string())?;
    let count = |c: &nvv_cooked::CookedCell| c.batches.iter().map(|b| b.indices.len() / 3).sum::<usize>();
    let was = count(&cell);
    let did = nvv_cooked::pieces::sort(&mut cell);
    if !did.changed() {
        return Ok(None);
    }
    if count(&cell) != was {
        return Err("its triangles do not add up: left as it was".into());
    }
    let new = cell.to_packed().map_err(|e| e.to_string())?;
    match nvv_cooked::CookedCell::from_bytes(&new) {
        Ok(again) if count(&again) == count(&cell) && again.batches.len() == cell.batches.len() => Ok(Some((new, did))),
        _ => Err("does not come out the same: left as it was".into()),
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "nvc" || x == "nvx") {
            out.push(p);
        }
    }
}

fn size_of(dir: &Path) -> u64 {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| if e.path().is_dir() { size_of(&e.path()) } else { e.metadata().map_or(0, |m| m.len()) }).sum()
}

/// Does `f` with each of 0..n, on every core.
fn on_all(n: usize, f: impl Fn(usize) + Sync) {
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= n {
                    break;
                }
                f(i);
            });
        }
    });
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dry = args.iter().any(|a| a == "--dry");
    let Some(cooked) = args.iter().find(|a| !a.starts_with('-')).map(PathBuf::from) else {
        eprintln!("usage: nvv-shrink <cooked dir> [--dry]");
        std::process::exit(2);
    };
    let t = Instant::now();
    let mut wrong = 0;
    let (mut all_before, mut all_after) = (0u64, 0u64);
    let kinds = [("rooms", "interiors"), ("the open world", nvv_cooked::EXTERIOR_DIR), ("the distant land", nvv_cooked::DISTANT_DIR), ("the middle distance", nvv_cooked::MID_DIR), ("collision", nvv_cooked::collision::COLLISION_DIR)];
    for (what, sub) in kinds {
        let mut files = Vec::new();
        walk(&cooked.join(sub), &mut files);
        files.sort();
        if files.is_empty() {
            continue;
        }
        let (before, after) = (AtomicU64::new(0), AtomicU64::new(0));
        let open_world = sub == nvv_cooked::EXTERIOR_DIR;
        let (farther, nearer) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let (changed, failed, done) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
        on_all(files.len(), |i| {
            let path = &files[i];
            let was = std::fs::metadata(path).map_or(0, |m| m.len());
            // (Those done already are told by their first bytes.)
            let made = std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| {
                if open_world {
                    if let Some((new, did)) = sorted(&b)? {
                        farther.fetch_add(did.farther, Ordering::Relaxed);
                        nearer.fetch_add(did.nearer, Ordering::Relaxed);
                        return Ok(Some(new));
                    }
                }
                smaller(&b)
            }).and_then(|new| {
                let Some(new) = new else { return Ok(was) };
                if !dry {
                    // Beside it first, then in its place: a power cut leaves the old one.
                    let tmp = path.with_extension("shrink");
                    std::fs::write(&tmp, &new).and_then(|_| std::fs::rename(&tmp, path)).map_err(|e| {
                        let _ = std::fs::remove_file(&tmp);
                        e.to_string()
                    })?;
                }
                changed.fetch_add(1, Ordering::Relaxed);
                Ok(new.len() as u64)
            });
            let now = made.unwrap_or_else(|e| {
                eprintln!("  {}: {e}", path.display());
                failed.fetch_add(1, Ordering::Relaxed);
                was
            });
            before.fetch_add(was, Ordering::Relaxed);
            after.fetch_add(now, Ordering::Relaxed);
            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
            if d % 2000 == 0 {
                println!("  {what}: {d} of {} files", files.len());
            }
        });
        let (b, a) = (before.into_inner(), after.into_inner());
        println!("{what}: {} files, {:.0} MB -> {:.0} MB ({} made smaller)", files.len(), b as f64 / MIB, a as f64 / MIB, changed.into_inner());
        if open_world {
            let m = |n: AtomicUsize| n.into_inner() as f64 / 1e6;
            println!("  {:.2}M triangles of it now drawn farther (doors, fences, mailboxes), {:.2}M nearer (scraps too small to see)", m(farther), m(nearer));
        }
        all_before += b;
        all_after += a;
        wrong += failed.into_inner();
    }
    // The actor models, in their pack.
    let failed = AtomicUsize::new(0);
    let made = |files: Vec<Vec<u8>>| -> Vec<Vec<u8>> {
        let out: Vec<std::sync::Mutex<Vec<u8>>> = files.into_iter().map(std::sync::Mutex::new).collect();
        on_all(out.len(), |i| {
            let mut b = out[i].lock().expect("one at a time");
            match smaller(&b) {
                Ok(Some(new)) => *b = new,
                Ok(None) => {}
                Err(e) => {
                    eprintln!("  a model: {e}");
                    failed.fetch_add(1, Ordering::Relaxed);
                }
            }
        });
        out.into_iter().map(|m| m.into_inner().expect("done")).collect()
    };
    if !dry {
        match nvv_cooked::texpak::repack(&cooked.join(nvv_cooked::texpak::PACK_DIR), "models", made) {
            Ok(Some((b, a))) => {
                println!("character and weapon models: {:.0} MB -> {:.0} MB", b as f64 / MIB, a as f64 / MIB);
                all_before += b;
                all_after += a;
            }
            Ok(None) => println!("character and weapon models: nothing to make smaller"),
            // A pack that does not read is not this step's to stop for: the packing step,
            // which comes next, mends it and says what is missing.
            Err(e) if matches!(e.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::InvalidData) => {
                println!("character and weapon models: {e}: left as they were, the packing step (texpak) mends them");
            }
            Err(e) => {
                eprintln!("character and weapon models: {e}: left as they were");
                wrong += 1;
            }
        }
    }
    let failed = failed.into_inner();
    if failed > 0 {
        println!("  {failed} models do not read: the packing step (texpak) leaves them out and says which steps make them again");
    }
    println!("in all: {:.2} GB -> {:.2} GB, {:.2} GB saved{}; {:.0} s", all_before as f64 / MIB / 1024.0, all_after as f64 / MIB / 1024.0, all_before.saturating_sub(all_after) as f64 / MIB / 1024.0, if dry { " (dry run: nothing written)" } else { "" }, t.elapsed().as_secs_f32());
    // What is left, by folder, for whoever looks for more to save.
    let mut left: BTreeMap<String, u64> = BTreeMap::new();
    for e in std::fs::read_dir(&cooked).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name == "_work" {
            continue;
        }
        let dir = e.path().is_dir();
        *left.entry(if dir { name } else { "(files of the folder itself)".into() }).or_default() += if dir { size_of(&e.path()) } else { e.metadata().map_or(0, |m| m.len()) };
    }
    let mut left: Vec<(String, u64)> = left.into_iter().collect();
    left.sort_by(|a, b| b.1.cmp(&a.1));
    println!("the cooked folder now, {:.2} GB:", left.iter().map(|l| l.1).sum::<u64>() as f64 / MIB / 1024.0);
    for (name, n) in left.iter().filter(|l| l.1 as f64 > 0.5 * MIB) {
        println!("  {:8.0} MB  {name}", *n as f64 / MIB);
    }
    if wrong > 0 {
        eprintln!("{wrong} file(s) could not be made smaller: they are as they were");
        std::process::exit(1);
    }
}
